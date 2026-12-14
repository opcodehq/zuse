//! The Workspace settings page: who you are here, a welcome after creating
//! or joining, members and pending invitations, the workspace's name and
//! defaults, every workspace you can switch to, cloud computers, and the
//! leave and delete actions behind confirmation dialogs.
use super::dialogs::Dialogs;
use super::style::{
    avatar, banner, count_label, danger, empty, expiry, invited_person, list_row, people_mark,
    person, plural, primary_with_glyph, role_description, role_label, secondary, section,
    small_primary, tag, text_button, titled_row, you,
};
use super::*;
use crate::cloud_settings::{kit, style as cs};
use crate::onboarding::look;

const ROLES: [&str; 5] = ["member", "developer", "admin", "billing", "owner"];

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

/// A member's name: their display name, else their email.
fn member_name(member: &Value) -> String {
    member["displayName"]
        .as_str()
        .filter(|name| !name.trim().is_empty() && *name != "Member")
        .or(member["email"].as_str())
        .unwrap_or("Workspace member")
        .to_owned()
}

/// "Switch" and the workspace shortcut as keycaps, beside the list's title.
fn switch_shortcut() -> Div {
    let keys: &[&str] = if cfg!(target_os = "macos") {
        &["⌘", "⌥", "W"]
    } else {
        &["Cmd", "Option", "W"]
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(look::muted())
        .child("Switch with")
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .children(keys.iter().map(|key| {
                    div()
                        .min_w(px(20.))
                        .h(px(20.))
                        .px(px(5.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.))
                        .border_1()
                        .border_color(look::hairline())
                        .bg(s::frame_bg())
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look::text())
                        .child(*key)
                })),
        )
}

/// A card holding one row per element.
fn rows_card(rows: Vec<AnyElement>) -> Div {
    look::card(rows)
}

impl TeamCard {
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

    /// The name of the member with membership `id`.
    fn name_of(&self, id: &str) -> String {
        self.data["members"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|member| member["id"] == id)
            .map(member_name)
            .unwrap_or_else(|| "this member".into())
    }

    pub(super) fn ask_remove(&mut self, id: String, cx: &mut Context<Self>) {
        let name = self.name_of(&id);
        let workspace = self.current_name();
        self.dialog_surface = Surface::Page;
        self.preview_member(
            Confirmation {
                title: format!("Remove {name}?"),
                message: format!(
                    "{name} loses access to {workspace} right away and their running work stops. You can invite them again later."
                ),
                details: vec![],
                action: "Remove member".into(),
                destructive: true,
                type_to_confirm: None,
                success: format!("{name} was removed from {workspace}."),
                method: methods::CLOUD_WORKSPACE_MEMBER_UPDATE,
                body: json!({"membershipId": id, "role": null}),
            },
            cx,
        );
    }

    pub(super) fn ask_role(&mut self, id: String, role: &'static str, cx: &mut Context<Self>) {
        let name = self.name_of(&id);
        let label = role_label(role);
        let article = if label.starts_with(['A', 'E', 'I', 'O', 'U']) {
            "an"
        } else {
            "a"
        };
        self.preview_member(
            Confirmation {
                title: format!("Make {name} {article} {label}?"),
                message: format!("{label}s: {}", role_description(role).to_lowercase()),
                details: vec![],
                action: "Change role".into(),
                destructive: false,
                type_to_confirm: None,
                success: format!("{name} is now {article} {label}."),
                method: methods::CLOUD_WORKSPACE_MEMBER_UPDATE,
                body: json!({"membershipId": id, "role": role}),
            },
            cx,
        );
    }

    pub(super) fn ask_leave(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.data["membershipId"].as_str().map(str::to_owned) else {
            return;
        };
        let workspace = self.current_name();
        self.preview_member(
            Confirmation {
                title: format!("Leave {workspace}?"),
                message: "You lose access right away and your running work here stops. An owner or admin can invite you back.".into(),
                details: vec![],
                action: "Leave workspace".into(),
                destructive: true,
                type_to_confirm: None,
                success: format!("You left {workspace}."),
                method: methods::CLOUD_WORKSPACE_MEMBER_UPDATE,
                body: json!({"membershipId": id, "role": null}),
            },
            cx,
        );
    }

    pub(super) fn ask_delete(&mut self, cx: &mut Context<Self>) {
        self.admin_request(
            methods::CLOUD_WORKSPACE_DELETION_REQUEST,
            json!({"previewOnly":true,"idempotencyKey":format!("workspace-delete-preview:{}",uuid::Uuid::new_v4()),"reason":"Review deletion from workspace settings"}),
            cx,
        );
    }

    fn rename_workspace(&mut self, cx: &mut Context<Self>) {
        let name = self.rename.read(cx).value(cx).trim().to_owned();
        if name.is_empty() || name == self.current_name() {
            return;
        }
        self.admin_request(
            methods::CLOUD_WORKSPACE_NAME_UPDATE,
            json!({"name":name,"expectedName":self.current_name(),"idempotencyKey":format!("workspace-rename:{}",uuid::Uuid::new_v4()),"reason":"Renamed in workspace settings"}),
            cx,
        );
    }

    /// Big avatar, name, your role and the head count, with Invite people.
    fn header(&self, role: &str, solo: bool, cx: &mut Context<Self>) -> Div {
        let name = self.current_name();
        let seed = self.selected_id().unwrap_or("local").to_owned();
        let admin = matches!(role, "owner" | "admin");
        let mut meta = vec![];
        if !role.is_empty() {
            meta.push(format!(
                "You're {} {}",
                if role == "owner" || role == "admin" {
                    "an"
                } else {
                    "a"
                },
                role_label(role)
            ));
        }
        if admin && let Some(members) = self.data["members"].as_array() {
            meta.push(plural(members.len(), "member", "members"));
        }
        if self.in_legacy_personal() {
            meta = vec!["Your personal space on this account".into()];
        }
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(avatar(&seed, &name, 44.))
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
                            .text_size(px(18.))
                            .line_height(px(24.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look::text())
                            .child(name),
                    )
                    .child(look::note(meta.join(" · "))),
            )
            .when(admin && !solo, |row| {
                row.child(
                    primary_with_glyph("workspace-invite-open", "plus", "Invite people", true)
                        .h(px(34.))
                        .on_click(cx.listener(|this, _, _, cx| this.open_invite(cx))),
                )
            })
    }

    /// Right after creating or joining: what this workspace is and what to do next.
    fn welcome_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        let welcome = self.welcome.clone()?;
        if self.selected_org() != Some(welcome.workspace.as_str()) {
            return None;
        }
        let (title, body) = if welcome.joined {
            (
                format!("Welcome to {}", welcome.name),
                format!(
                    "{} added you as {} {}. Repositories, agents and connections here are shared with you; your chats stay private until you share them.",
                    welcome.inviter.clone().unwrap_or_else(|| "An admin".into()),
                    if welcome.role == "admin" || welcome.role == "owner" {
                        "an"
                    } else {
                        "a"
                    },
                    role_label(&welcome.role),
                ),
            )
        } else {
            (
                format!("{} is ready", welcome.name),
                "Invite your team, then connect GitHub so agents can work on your repositories."
                    .to_owned(),
            )
        };
        let mut actions = div().flex().items_center().gap(px(8.));
        if welcome.joined {
            actions = actions.child(
                small_primary(
                    "workspace-welcome-agents",
                    "Connect your AI subscriptions",
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.welcome = None;
                    cx.emit(Request {
                        id: 0,
                        method: OPEN_CONNECTIONS,
                        params: json!({"scope":"personal"}),
                    });
                    cx.notify();
                })),
            );
        } else if self.can_invite() == Some(true)
            && self.data["members"]
                .as_array()
                .is_some_and(|members| members.len() > 1)
        {
            // With nobody else here yet, Members already leads with Invite people.
            actions = actions.child(
                small_primary("workspace-welcome-invite", "Invite people", true)
                    .on_click(cx.listener(|this, _, _, cx| this.open_invite(cx))),
            );
        }
        actions = actions.child(
            text_button("workspace-welcome-dismiss", "Dismiss").on_click(cx.listener(
                |this, _, _, cx| {
                    this.welcome = None;
                    cx.notify();
                },
            )),
        );
        Some(
            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(14.))
                .p(px(18.))
                .rounded(px(look::CARD_RADIUS))
                .border_1()
                .border_color(kit::accent().opacity(0.35))
                .bg(kit::accent().opacity(0.07))
                .child(
                    crate::assets::icon("check-circle")
                        .size(px(20.))
                        .mt(px(1.))
                        .text_color(kit::accent()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(15.))
                                .line_height(px(22.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(look::text())
                                .child(title),
                        )
                        .child(look::note(body))
                        .child(div().pt(px(8.)).child(actions)),
                ),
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
                .w(px(116.))
                .h(px(30.))
                .text_size(px(13.))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_menu(key.clone(), cx))),
        );
        if !open {
            return select.into_any_element();
        }
        let mut menu = kit::menu_surface()
            .id(("member-role-menu", index))
            .role(Role::Menu)
            .w(px(280.));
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
                        this.dialog_surface = Surface::Page;
                        this.ask_role(id.clone(), choice, cx);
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
                this.ask_remove(remove_id.clone(), cx);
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
        let email = action["email"].as_str().unwrap_or("them").to_owned();
        if let Some(id) = action["revoke"].as_str() {
            self.mutate_saying(
                methods::CLOUD_WORKSPACE_INVITE_REVOKE,
                json!({"invitationId":id}),
                format!("Cancelled the invitation to {email}."),
                cx,
            );
        } else if let Some(id) = action["resend"].as_str() {
            self.mutate_saying(
                methods::CLOUD_WORKSPACE_INVITE_RESEND,
                json!({"invitationId":id}),
                format!("Sent the invitation to {email} again."),
                cx,
            );
        } else if let Some(cleanup) = action.get("cleanup") {
            let label = cleanup["label"].as_str().unwrap_or("Change").to_owned();
            let mut body = cleanup.clone();
            if let Some(object) = body.as_object_mut() {
                object.remove("label");
            }
            self.dialog_surface = Surface::Page;
            self.confirmation = Some(Confirmation {
                title: format!("{label} this cloud computer?"),
                message: if label == "Delete" {
                    "Its disk and anything not pushed are gone for good.".into()
                } else {
                    "Kept data keeps costing storage until it's deleted.".into()
                },
                details: vec![],
                action: format!("{label} computer"),
                destructive: label == "Delete",
                type_to_confirm: None,
                success: format!("{label} requested."),
                method: methods::CLOUD_WORKSPACE_CLEANUP,
                body,
            });
        }
    }

    fn members_section(&self, role: &str, cx: &mut Context<Self>) -> Div {
        let admin = matches!(role, "owner" | "admin");
        let owner = role == "owner";
        let members = self.data["members"].as_array().cloned().unwrap_or_default();
        if !admin {
            // Only owners and admins read the roster.
            let name = self
                .account_name
                .clone()
                .unwrap_or_else(|| "You".to_owned());
            let me = self.data["membershipId"]
                .as_str()
                .unwrap_or("me")
                .to_owned();
            return section(
                "Members",
                None,
                rows_card(vec![
                    titled_row(
                        true,
                        person(&me, &name, 32.).into_any_element(),
                        name,
                        Some(you()),
                        role_description(role),
                        Some(tag(role_label(role)).into_any_element()),
                    )
                    .into_any_element(),
                    div()
                        .px(px(14.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(look::hairline())
                        .bg(s::frame_bg().opacity(0.5))
                        .child(look::note(
                            "Owners and admins manage who's in this workspace and what they can do.",
                        ))
                        .into_any_element(),
                ]),
            );
        }
        let me = self.data["membershipId"].as_str().unwrap_or_default();
        let mut rows = vec![];
        for (index, member) in members.iter().enumerate() {
            let id = member["id"].as_str().unwrap_or_default().to_owned();
            let current = member["role"].as_str().unwrap_or("member").to_owned();
            let email = member["email"].as_str().unwrap_or("").to_owned();
            let name = member_name(member);
            let mine = id == me;
            let editable = !mine && (owner || current != "owner");
            let trailing = if editable {
                self.role_select(index, &id, &current, owner, cx)
            } else {
                tag(role_label(&current)).into_any_element()
            };
            rows.push(
                titled_row(
                    index == 0,
                    person(&id, &name, 32.).into_any_element(),
                    name.clone(),
                    mine.then(you),
                    if email == name { String::new() } else { email },
                    Some(trailing),
                )
                .into_any_element(),
            );
        }
        if members.len() <= 1 {
            let waiting = self.data["invitations"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|invitation| invitation["state"] == "pending")
                .count();
            let (title, body, label) = if waiting > 0 {
                (
                    format!(
                        "Waiting for {} to join",
                        plural(waiting, "person", "people")
                    ),
                    "They'll appear here once they accept. Invite anyone else you work with.",
                    "Invite more",
                )
            } else {
                (
                    "It's just you here".to_owned(),
                    "Invite teammates to share repositories, agents and billing. They get an email with a link to join.",
                    "Invite people",
                )
            };
            rows.push(
                div()
                    .border_t_1()
                    .border_color(look::hairline())
                    .child(empty(
                        people_mark(),
                        title,
                        body,
                        Some(
                            primary_with_glyph("workspace-invite-empty", "plus", label, true)
                                .h(px(34.))
                                .on_click(cx.listener(|this, _, _, cx| this.open_invite(cx)))
                                .into_any_element(),
                        ),
                    ))
                    .into_any_element(),
            );
        }
        section(
            "Members",
            Some(count_label(plural(members.len(), "member", "members")).into_any_element()),
            rows_card(rows),
        )
    }

    /// Invitations this workspace sent that nobody has accepted yet.
    fn invitations_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let invitations: Vec<Value> = self.data["invitations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|invitation| {
                matches!(invitation["state"].as_str(), Some("pending" | "expired"))
            })
            .cloned()
            .collect();
        if invitations.is_empty() {
            return None;
        }
        let busy = self.pending.is_some() || self.invite.sending();
        let mut rows = vec![];
        for (index, invitation) in invitations.iter().enumerate() {
            let id = invitation["id"].as_str().unwrap_or_default().to_owned();
            let email = invitation["email"]
                .as_str()
                .unwrap_or("Pending invitation")
                .to_owned();
            let when = invitation["expiresAt"].as_str().and_then(expiry);
            let expired = invitation["state"] == "expired" || when.as_deref() == Some("Expired");
            let detail = if expired {
                "This invitation expired before they joined".to_owned()
            } else {
                match when {
                    Some(when) => format!("Invited as Member · {when}"),
                    None => "Invited as Member".to_owned(),
                }
            };
            let trailing = if expired {
                let again = email.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(tag("Expired"))
                    .child(
                        secondary(("workspace-invite-again", index), "Invite again").when(
                            !busy,
                            |button| {
                                button.on_click(cx.listener(move |this, _, _, cx| {
                                    this.invite_again(again.clone(), cx)
                                }))
                            },
                        ),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(tag("Pending"))
                    .child(self.row_menu(
                        format!("invite:{id}"),
                        SharedString::from(format!("workspace-invite-actions-{index}")),
                        "Invitation actions",
                        vec![
                            (
                                SharedString::from(format!("workspace-resend-invite-{index}")),
                                "refresh",
                                "Send again",
                                false,
                                json!({"resend":id,"email":email}),
                            ),
                            (
                                SharedString::from(format!("workspace-revoke-invite-{index}")),
                                "close-circle",
                                "Cancel invitation",
                                true,
                                json!({"revoke":id,"email":email}),
                            ),
                        ],
                        cx,
                    ))
                    .into_any_element()
            };
            rows.push(
                list_row(
                    index == 0,
                    Some(invited_person(&email, 32.).into_any_element()),
                    email,
                    detail,
                    Some(trailing),
                )
                .into_any_element(),
            );
        }
        let pending = invitations
            .iter()
            .filter(|invitation| invitation["state"] == "pending")
            .count();
        Some(section(
            "Pending invitations",
            Some(count_label(format!("{pending} waiting")).into_any_element()),
            rows_card(rows),
        ))
    }

    /// The workspace's name, for owners and admins.
    fn general_section(&self, cx: &mut Context<Self>) -> Div {
        let typed = self.rename.read(cx).value(cx);
        let changed = !typed.trim().is_empty() && typed.trim() != self.current_name();
        let saving = matches!(
            self.pending,
            Some((_, Kind::Admin(methods::CLOUD_WORKSPACE_NAME_UPDATE)))
        );
        let enabled = changed && self.pending.is_none();
        section(
            "General",
            None,
            rows_card(vec![
                div()
                    .px(px(14.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .w(px(180.))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(look::text())
                                    .child("Workspace name"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(look::muted())
                                    .child("Shown to everyone here"),
                            ),
                    )
                    .child(
                        look::field()
                            .h(px(36.))
                            .flex_1()
                            .min_w_0()
                            .child(div().flex_1().min_w_0().child(self.rename.clone())),
                    )
                    .child(
                        small_primary(
                            "workspace-rename",
                            if saving { "Saving…" } else { "Save" },
                            enabled,
                        )
                        .h(px(34.))
                        .when(enabled, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| this.rename_workspace(cx)))
                        }),
                    )
                    .into_any_element(),
            ]),
        )
    }

    fn workspaces_section(&self, cx: &mut Context<Self>) -> Div {
        let selected = self.selected_id().map(str::to_owned);
        let busy = self.pending.is_some();
        let mut rows = vec![];
        for (index, workspace) in self.workspaces.clone().into_iter().enumerate() {
            let Some(id) = workspace["id"].as_str().map(str::to_owned) else {
                continue;
            };
            let name = self.workspace_name(&workspace);
            let active = selected.as_deref() == Some(id.as_str());
            let role = role_label(workspace["role"].as_str().unwrap_or("member"));
            let subtitle = if is_legacy_personal(&workspace) {
                "Personal · Owner".to_owned()
            } else {
                role.to_owned()
            };
            let trailing = if active {
                // Same box as the "Switch" button so the right edge lines up.
                div()
                    .flex_none()
                    .h(px(30.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(7.))
                    .bg(kit::accent().opacity(0.1))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(look::text())
                    .child(
                        crate::assets::icon("check")
                            .size(px(12.))
                            .text_color(kit::accent()),
                    )
                    .child("Current")
                    .into_any_element()
            } else {
                secondary(("workspace-switch", index), "Switch")
                    .when(!busy, |button| {
                        button.on_click(cx.listener(move |this, _, _, cx| {
                            this.select_workspace(id.clone(), cx);
                        }))
                    })
                    .into_any_element()
            };
            rows.push(
                list_row(
                    rows.is_empty(),
                    Some(
                        avatar(workspace["id"].as_str().unwrap_or(""), &name, 32.)
                            .into_any_element(),
                    ),
                    name,
                    subtitle,
                    Some(trailing),
                )
                .into_any_element(),
            );
        }
        if self.available {
            let first = rows.is_empty();
            rows.push(
                div()
                    .id("workspace-create-open")
                    .role(Role::Button)
                    .aria_label("Create workspace")
                    .tab_index(0)
                    .w_full()
                    .min_h(px(60.))
                    .px(px(14.))
                    .py(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .cursor_pointer()
                    .when(!first, |v| v.border_t_1().border_color(look::hairline()))
                    .hover(|v| v.bg(s::frame_bg()))
                    .child(
                        div()
                            .size(px(32.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            // The workspace avatars' corner (`avatar`: 28% of 32).
                            .rounded(px(9.))
                            .border_1()
                            .border_dashed()
                            .border_color(look::muted().opacity(0.5))
                            .child(
                                crate::assets::icon("plus")
                                    .size(px(14.))
                                    .text_color(look::muted()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look::muted())
                            .child("Create workspace"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.open_create_on(Surface::Page, cx)))
                    .into_any_element(),
            );
        }
        section(
            "Your workspaces",
            Some(switch_shortcut().into_any_element()),
            rows_card(rows),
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
        let mut rows = vec![];
        for (index, resource) in resources.into_iter().enumerate() {
            let id = resource["resourceId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let state = resource["state"].as_str().unwrap_or("unknown").to_owned();
            let created = resource["createdAt"]
                .as_i64()
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map(|date| format!("Created {}", date.format("%b %-d")))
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
                "ready" => kit::Tone::Ready,
                "paused" | "archived" => kit::Tone::Neutral,
                "failed" | "error" => kit::Tone::Error,
                _ => kit::Tone::Progress,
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
            rows.push(
                list_row(
                    index == 0,
                    Some(look::glyph_tile("cloud").into_any_element()),
                    "Cloud computer",
                    subtitle,
                    Some(trailing.into_any_element()),
                )
                .into_any_element(),
            );
        }
        Some(section("Cloud computers", None, rows_card(rows)))
    }

    /// Leave (everyone with a membership) and delete (owners), each behind a dialog.
    fn leave_and_delete(&self, role: &str, cx: &mut Context<Self>) -> Option<Div> {
        let member = self.data["membershipId"].is_string();
        if !member && role != "owner" {
            return None;
        }
        let name = self.current_name();
        let mut rows = vec![];
        if member {
            rows.push(
                list_row(
                    true,
                    None,
                    "Leave workspace",
                    format!("You lose access to {name} and your running work stops."),
                    Some(
                        secondary("workspace-leave", "Leave…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dialog_surface = Surface::Page;
                                this.ask_leave(cx)
                            }))
                            .into_any_element(),
                    ),
                )
                .into_any_element(),
            );
        }
        if role == "owner" {
            let status = self
                .administration
                .get(methods::CLOUD_WORKSPACE_DELETION)
                .and_then(|status| status["deletion"]["state"].as_str())
                .map(|state| state.replace('_', " "));
            rows.push(
                list_row(
                    rows.is_empty(),
                    None,
                    "Delete workspace",
                    status
                        .map(|status| format!("Deletion {status}."))
                        .unwrap_or_else(|| {
                            "Cancels billing, stops cloud computers and removes workspace data for everyone."
                                .into()
                        }),
                    Some(
                        danger("workspace-delete-preview", "Delete…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dialog_surface = Surface::Page;
                                this.ask_delete(cx)
                            }))
                            .into_any_element(),
                    ),
                )
                .into_any_element(),
            );
        }
        Some(section("Leave or delete", None, rows_card(rows)))
    }

    /// A centred state in place of the page: loading, empty, failed, off.
    fn whole_page(
        &self,
        mark: AnyElement,
        title: &str,
        body: &str,
        action: Option<AnyElement>,
    ) -> Div {
        rows_card(vec![
            div()
                .py(px(28.))
                .child(empty(mark, title.to_owned(), body.to_owned(), action))
                .into_any_element(),
        ])
    }

    /// Fills the rename field with the current name once it is known.
    fn seed_rename(&mut self, cx: &mut Context<Self>) {
        if self.selected_org().is_none() || self.workspaces.is_empty() {
            return;
        }
        let name = self.current_name();
        if self.rename_seed.as_deref() != Some(name.as_str()) {
            self.rename_seed = Some(name.clone());
            self.rename
                .update(cx, |input, cx| input.set_value(name, cx));
        }
    }
}

impl Render for TeamCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.reset_inputs {
            let (name, email, events) = Self::inputs(window, cx);
            self.name = name;
            self.email = email;
            self._input_events = events;
            self.rename = cx.new(|cx| TextInput::new("Workspace name", window, cx));
            self._input_events
                .push(cx.observe(&self.rename, |_, _, cx| cx.notify()));
            self.confirm_input = cx.new(|cx| TextInput::new("Workspace name", window, cx));
            self._input_events
                .push(cx.observe(&self.confirm_input, |_, _, cx| cx.notify()));
            self.automation = automation::Form::new(window, cx);
            self.rename_seed = None;
            self.reset_inputs = false;
        }
        self.seed_rename(cx);
        let mut page = div()
            .flex()
            .flex_col()
            .gap(px(28.))
            .w_full()
            .child(Dialogs(cx.entity(), Surface::Page));
        if self.owner.is_none() {
            return page
                .child(self.whole_page(
                    people_mark().into_any_element(),
                    "Sign in to use workspaces",
                    "Workspaces share repositories, agents and billing with your team. Sign in from General to create or join one.",
                    None,
                ))
                .into_any_element();
        }
        if let Some((_, text)) = &self.flash {
            page = page.child(banner("check-circle", kit::accent(), text.clone(), None));
        }
        let error = self.error.clone().or(self.incoming.error.clone());
        let nothing_loaded = !self.workspaces_loaded;
        if let Some(error) = error.clone()
            && !(self.confirmation.is_some() || self.create_open)
            && !nothing_loaded
        {
            page = page.child(banner(
                "danger-triangle",
                s::destructive_text(),
                error,
                Some(
                    text_button("workspace-retry", "Try again")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.error = None;
                            this.refresh_workspace_settings(cx)
                        }))
                        .into_any_element(),
                ),
            ));
        }
        if nothing_loaded {
            return match error {
                Some(error) if self.pending.is_none() => page.child(
                    self.whole_page(
                        crate::assets::icon("danger-triangle")
                            .size(px(22.))
                            .text_color(s::destructive_text())
                            .into_any_element(),
                        "Couldn't load your workspaces",
                        &error,
                        Some(
                            small_primary("workspace-retry-load", "Try again", true)
                                .h(px(34.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.error = None;
                                    this.refresh_workspace_settings(cx)
                                }))
                                .into_any_element(),
                        ),
                    ),
                ),
                _ => page.child(self.whole_page(
                    look::spinner("workspace-loading", 20.),
                    "Loading your workspace",
                    "Checking your workspaces and invitations…",
                    None,
                )),
            }
            .into_any_element();
        }
        if self.needs_team() && !self.available {
            return page
                .child(self.whole_page(
                    people_mark().into_any_element(),
                    "Workspaces aren't turned on here",
                    "This server hasn't enabled team workspaces yet. Everything you do stays on your account in the meantime.",
                    None,
                ))
                .into_any_element();
        }
        if self.needs_team() {
            let create = small_primary(
                "workspace-create-first",
                "Create a workspace",
                self.pending.is_none(),
            )
            .h(px(36.))
            .on_click(cx.listener(|view, _, _, cx| view.open_create_on(Surface::Page, cx)))
            .into_any_element();
            return page
                .when_some(self.pending_invitations(cx), |page, section| {
                    page.child(section)
                })
                .child(self.whole_page(
                    people_mark().into_any_element(),
                    if self.incoming.rows.is_empty() {
                        "Create your first workspace"
                    } else {
                        "Or start your own"
                    },
                    "A workspace holds your team's repositories, agents and billing. Create one, then invite people.",
                    Some(create),
                ))
                .into_any_element();
        }
        if let Some(welcome) = self.welcome_card(cx) {
            page = page.child(welcome);
        }
        if let Some(invitations) = self.pending_invitations(cx) {
            page = page.child(invitations);
        }
        let role = self.role().unwrap_or("").to_owned();
        let admin = matches!(role.as_str(), "owner" | "admin");
        let solo = admin
            && self.data["members"]
                .as_array()
                .is_some_and(|members| members.len() <= 1);
        page = page.child(self.header(&role, solo, cx));
        if self.selected_org().is_some() {
            if self.data.is_null() && self.pending.is_some() {
                page = page.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(look::spinner("workspace-team-loading", 14.))
                        .child(look::note("Loading members…")),
                );
            } else if !role.is_empty() && self.data.is_object() {
                page = page.child(self.members_section(&role, cx));
                if admin {
                    if let Some(invitations) = self.invitations_section(cx) {
                        page = page.child(invitations);
                    }
                    page = page.child(self.general_section(cx));
                }
            }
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
        if self.selected_org().is_some()
            && let Some(danger) = self.leave_and_delete(&role, cx)
        {
            page = page.child(danger);
        }
        page.into_any_element()
    }
}

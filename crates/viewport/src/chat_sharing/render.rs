use super::*;
use crate::privacy::SensitiveText;

fn access_label(permission: &str) -> &'static str {
    if permission == "edit" {
        "Write"
    } else {
        "Read"
    }
}

fn avatar(seed: &str, label: &str) -> Div {
    crate::workspace_team::avatar(seed, label, 24.)
}

fn heading(text: &'static str) -> Div {
    div()
        .px(px(12.))
        .pt(px(8.))
        .pb(px(2.))
        .text_size(px(11.))
        .text_color(rgb(MUTED))
        .child(text)
}

fn separator() -> Div {
    div().h(px(1.)).my(px(6.)).bg(s::card_border())
}

fn person(seed: &str, name: &str, email: &str) -> Div {
    let title = if name.is_empty() { email } else { name };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .flex_1()
        .min_w_0()
        .child(avatar(seed, title))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(s::title_text(title.to_owned()).truncate())
                .when(!name.is_empty() && !email.is_empty(), |stack| {
                    stack.child(s::description_text(email.to_owned()).truncate())
                }),
        )
}

fn row() -> Div {
    div()
        .min_h(px(40.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
}

fn contain_activation(event: &KeyDownEvent, _: &mut Window, cx: &mut App) {
    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
        cx.stop_propagation();
    }
}

pub(super) type Choose = Rc<dyn Fn(&mut ChatSharing, &'static str, &mut Context<ChatSharing>)>;
pub(super) type Remove = Rc<dyn Fn(&mut ChatSharing, &mut Context<ChatSharing>)>;

/// One select's contents: what it's called, its options and, for a
/// person, how to remove them.
pub(super) struct SelectSpec {
    pub id: SharedString,
    pub key: Menu,
    pub current: String,
    pub label: String,
    pub width: f32,
    pub options: Vec<(&'static str, String, SharedString)>,
    pub choose: Choose,
    pub remove: Option<Remove>,
}

impl ChatSharing {
    fn button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let watching = self.watching();
        let shared = watching.is_some();
        let label: SharedString = match watching {
            None => "Share".into(),
            Some(0) => "Shared".into(),
            Some(count) => format!("{count} watching").into(),
        };
        div()
            .id("chat-share-button")
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_expanded(self.open)
            .min_w(px(BUTTON_WIDTH))
            .px(px(8.))
            .h(px(26.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .rounded(px(7.))
            .text_size(px(12.))
            .text_color(rgb(TEXT))
            .whitespace_nowrap()
            .child(if shared {
                div()
                    .size(px(6.))
                    .mx(px(3.))
                    .rounded_full()
                    .bg(kit::accent())
                    .into_any_element()
            } else {
                crate::assets::icon("tool-agent")
                    .size(px(14.))
                    .text_color(rgb(MUTED))
                    .into_any_element()
            })
            .child(label)
            .tab_index(0)
            .cursor_pointer()
            .when(self.open, |button| button.bg(s::frame_bg()))
            .hover(|button| button.bg(s::frame_bg()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    if this.dismissed_at.take() == Some(event.position) {
                        return;
                    }
                    this.toggle(cx);
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "enter" | "space" if !event.is_held => this.toggle(cx),
                    "escape" if this.open => this.close(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
    }

    /// The same select the Workspace page uses for member roles. Readers
    /// get plain text.
    pub(super) fn select(
        &self,
        spec: SelectSpec,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let SelectSpec {
            id,
            key,
            current,
            label,
            width,
            options,
            choose,
            remove,
        } = spec;
        if !enabled {
            return s::description_text(label).flex_none().into_any_element();
        }
        let open = self.menu.as_ref() == Some(&key);
        let toggle = key.clone();
        let saving = match self.pending {
            Some((_, Kind::Link)) => self.changing.is_some(),
            pending => pending.is_some(),
        };
        let mut select = div().relative().flex_none().child(
            kit::select_trigger(id.clone(), label, open)
                .w(px(width))
                .on_key_down(contain_activation)
                // Asking a link's computer again and again isn't a change.
                .when(saving, |v| v.opacity(0.6))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = if this.menu.as_ref() == Some(&toggle) {
                        None
                    } else {
                        Some(toggle.clone())
                    };
                    cx.notify();
                })),
        );
        if !open {
            return select.into_any_element();
        }
        let mut menu = kit::menu_surface()
            .id(SharedString::from(format!("{id}-menu")))
            .role(Role::Menu)
            .w(px(240.));
        for (value, text, description) in options {
            let selected = value == current;
            let choose = choose.clone();
            menu = menu.child(
                kit::select_option(
                    SharedString::from(format!("{id}-{value}")),
                    text,
                    description,
                    selected,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    if !selected {
                        choose(this, value, cx);
                    }
                    cx.notify();
                })),
            );
        }
        if let Some(remove) = remove {
            menu = menu.child(kit::menu_separator()).child(
                kit::menu_item(
                    SharedString::from(format!("{id}-remove")),
                    "close-circle",
                    "Remove access",
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    remove(this, cx);
                    cx.notify();
                })),
            );
        }
        let dismiss = cx.entity().downgrade();
        let menu = menu.on_mouse_down_out(move |_, _, cx| {
            let _ = dismiss.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            });
        });
        select = select.child(
            div().absolute().bottom_0().right_0().size_0().child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .offset(point(px(0.), px(4.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(menu),
                )
                .priority(4),
            ),
        );
        select.into_any_element()
    }

    fn access_options() -> Vec<(&'static str, String, SharedString)> {
        vec![
            ("view", "Read".into(), "Can read the chat.".into()),
            ("edit", "Write".into(), "Can also send messages.".into()),
        ]
    }

    fn suggestions(&self, cx: &mut Context<Self>) -> Option<Div> {
        let query = self.query.read(cx).value(cx).trim().to_lowercase();
        if query.is_empty() {
            return None;
        }
        let matches: Vec<Value> = self
            .candidates()
            .into_iter()
            .filter(|candidate| {
                ["displayName", "email"].iter().any(|key| {
                    candidate[*key]
                        .as_str()
                        .is_some_and(|text| text.to_lowercase().contains(&query))
                })
            })
            .take(6)
            .collect();
        let mut list = div().flex().flex_col().px(px(6.)).pt(px(4.));
        if matches.is_empty() {
            return Some(
                list.child(
                    row()
                        .px(px(6.))
                        .child(s::description_text("No matching people in this workspace")),
                ),
            );
        }
        for (index, candidate) in matches.into_iter().enumerate() {
            let Some(id) = candidate["membershipId"].as_str().map(str::to_owned) else {
                continue;
            };
            let name = candidate["displayName"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let email = candidate["email"].as_str().unwrap_or_default().to_owned();
            list = list.child(
                row()
                    .id(("chat-share-candidate", index))
                    .role(Role::ListBoxOption)
                    .aria_label(if name.is_empty() {
                        email.clone()
                    } else {
                        name.clone()
                    })
                    .tab_index(0)
                    .px(px(6.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|row| row.bg(s::frame_bg()))
                    .child(person(&id, &name, &email))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .child(crate::assets::icon("plus").size(px(12.)))
                            .child("Add"),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.add_grant(id.clone(), cx))),
            );
        }
        Some(list)
    }

    pub(super) fn popover(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let manage = self.can_manage();
        let busy = self.pending.is_some();
        let mut panel = kit::menu_surface()
            .id("chat-share-popover")
            .role(Role::Dialog)
            .aria_label("Share")
            .w(px(POPOVER_WIDTH))
            .max_h(px(620.))
            .p(px(0.))
            .py(px(6.))
            .rounded(px(s::FRAME_RADIUS))
            .overflow_hidden()
            .child(
                div()
                    .px(px(12.))
                    .pt(px(4.))
                    .pb(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("Share"),
                    )
                    .when(busy && !self.data.is_null(), |row| {
                        row.child(kit::pill("Saving", Tone::Progress))
                    }),
            );
        if self.data.is_null() {
            let body = if let Some(error) = &self.error {
                row()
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
                        kit::quiet_button("chat-share-retry", "Retry")
                            .on_click(cx.listener(|this, _, _, cx| this.open_popover(cx))),
                    )
            } else {
                row().child(s::description_text("Loading…"))
            };
            return panel.child(body);
        }
        let creator = &self.data["creator"];
        let creator_name = creator["displayName"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let creator_email = creator["email"].as_str().unwrap_or_default().to_owned();
        let creator_id = creator["membershipId"]
            .as_str()
            .unwrap_or("creator")
            .to_owned();
        if manage {
            panel = panel
                .child(
                    div().px(px(12.)).child(
                        s::field()
                            .border_color(s::card_border())
                            .w_full()
                            .child(div().flex_1().min_w_0().child(self.query.clone())),
                    ),
                )
                .children(self.suggestions(cx));
        } else {
            let mine = self.data["yourPermission"].as_str().unwrap_or("view");
            let shared_by = if creator_name.is_empty() {
                creator_email.clone()
            } else {
                creator_name.clone()
            };
            panel = panel.child(
                row()
                    .min_h(px(0.))
                    .pb(px(4.))
                    .child(kit::pill(
                        if mine == "edit" {
                            "You can write"
                        } else {
                            "You can read"
                        },
                        Tone::Neutral,
                    ))
                    .when(!shared_by.is_empty(), |row| {
                        row.child(s::description_text(format!("Shared by {shared_by}")).truncate())
                    }),
            );
        }
        let mut people = div()
            .flex()
            .flex_col()
            .child(heading("People with access"))
            .child(
                row()
                    .child(person(&creator_id, &creator_name, &creator_email))
                    .child(s::description_text("Owner").flex_none()),
            );
        let grants = self.data["grants"].as_array().cloned().unwrap_or_default();
        for (index, grant) in grants.iter().enumerate() {
            let Some(id) = grant["membershipId"].as_str().map(str::to_owned) else {
                continue;
            };
            let name = grant["displayName"].as_str().unwrap_or_default().to_owned();
            let email = grant["email"].as_str().unwrap_or_default().to_owned();
            let current = grant["permission"].as_str().unwrap_or("view").to_owned();
            let target = id.clone();
            let choose: Choose =
                Rc::new(move |this, value, cx| this.set_grant(&target, Some(value), cx));
            let removed = id.clone();
            let remove: Remove = Rc::new(move |this, cx| this.set_grant(&removed, None, cx));
            people = people.child(row().child(person(&id, &name, &email)).child(self.select(
                SelectSpec {
                    id: SharedString::from(format!("chat-share-grant-{index}")),
                    key: Menu::Grant(id.clone()),
                    label: access_label(&current).into(),
                    current,
                    width: 84.,
                    options: Self::access_options(),
                    choose,
                    remove: Some(remove),
                },
                manage,
                cx,
            )));
        }
        panel = panel.child(people);

        let workspace = self.data["workspaceName"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("your workspace")
            .to_owned();
        let audience = self.audience().to_owned();
        let permission = self.permission().to_owned();
        let organization = audience == "organization";
        let everyone = format!("Everyone at {workspace}");
        let general_permission = permission.clone();
        let choose_audience: Choose =
            Rc::new(move |this, value, cx| this.set_general(value, &general_permission, cx));
        let general_audience = audience.clone();
        let choose_permission: Choose =
            Rc::new(move |this, value, cx| this.set_general(&general_audience, value, cx));
        panel = panel
            .child(separator())
            .child(heading("General access"))
            .child(
                row()
                    .child(kit::icon_tile(
                        if organization { "globe" } else { "eye-closed" },
                        24.,
                    ))
                    .child(div().flex_1().min_w_0().flex().child(self.select(
                        SelectSpec {
                            id: "chat-share-audience".into(),
                            key: Menu::Audience,
                            current: audience.clone(),
                            label: if organization {
                                everyone.clone()
                            } else {
                                "Only people added".into()
                            },
                            width: 190.,
                            options: vec![
                                (
                                    "private",
                                    "Only people added".into(),
                                    "Nobody else sees it.".into(),
                                ),
                                (
                                    "organization",
                                    everyone,
                                    "Everyone in the workspace.".into(),
                                ),
                            ],
                            choose: choose_audience,
                            remove: None,
                        },
                        manage,
                        cx,
                    )))
                    .when(organization, |row| {
                        row.child(self.select(
                            SelectSpec {
                                id: "chat-share-permission".into(),
                                key: Menu::Permission,
                                current: permission.clone(),
                                label: access_label(&permission).into(),
                                width: 84.,
                                options: Self::access_options(),
                                choose: choose_permission,
                                remove: None,
                            },
                            manage,
                            cx,
                        ))
                    }),
            );
        if manage && self.write_shared() {
            panel = panel.child(
                div()
                    .id("chat-share-write-warning")
                    .role(Role::Status)
                    .mx(px(12.))
                    .mt(px(4.))
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        crate::assets::icon("danger-triangle")
                            .size(px(12.))
                            .mt(px(2.))
                            .flex_none()
                            .text_color(rgb(MUTED)),
                    )
                    .child(s::description_text(WRITE_WARNING).flex_1().min_w_0()),
            );
        }
        if let Some(text) = self.error.clone().or_else(|| self.note.clone()) {
            let error = self.error.is_some();
            panel = panel.child(
                div()
                    .mx(px(12.))
                    .mt(px(4.))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(if error {
                        s::destructive_text()
                    } else {
                        rgb(MUTED).into()
                    })
                    .child(SensitiveText::new(text)),
            );
        }
        let copied = self.copied.is_some();
        panel.child(separator()).child(
            div().px(px(6.)).child(
                kit::menu_item(
                    "chat-share-copy-link",
                    if copied { "check" } else { "copy" },
                    if copied { "Copied" } else { "Copy link" },
                    false,
                )
                .on_key_down(contain_activation)
                .on_click(cx.listener(|this, _, _, cx| this.copy_link(cx))),
            ),
        )
    }
}

impl Render for ChatSharing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.subject == Subject::Hidden {
            return div().into_any_element();
        }
        let button = self.button(cx);
        let mut root = div().relative().flex_none().child(button);
        if self.open && matches!(self.subject, Subject::Local(_)) {
            root = root.child(self.link_dialog(window, cx));
        } else if self.open {
            let dismiss = cx.entity().downgrade();
            let popover = self
                .popover(cx)
                .on_mouse_down_out(move |event: &MouseDownEvent, _, cx| {
                    let position = event.position;
                    let _ = dismiss.update(cx, |this, cx| {
                        // A press inside an open select's menu is outside
                        // this panel; that menu handles it.
                        if this.menu.is_some() {
                            return;
                        }
                        this.open = false;
                        this.dismissed_at = Some(position);
                        cx.notify();
                    });
                })
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        if this.menu.take().is_none() {
                            this.open = false;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                }));
            root = root.child(
                div().absolute().bottom_0().right_0().size_0().child(
                    deferred(
                        anchored()
                            .anchor(Anchor::TopRight)
                            .snap_to_window_with_margin(px(8.))
                            .child(popover.mt(px(6.))),
                    )
                    .priority(3),
                ),
            );
        }
        root.into_any_element()
    }
}

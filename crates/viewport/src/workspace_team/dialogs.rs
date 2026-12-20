//! The card's dialogs: create a workspace, invite people, and confirm a
//! change. Each is drawn by the surface that opened it ([`Surface`]).
use super::style::{avatar, danger_fill, small_primary, text_button};
use super::*;
use crate::onboarding::look;

/// Draws whichever dialog `surface` owns, centred over the window.
#[derive(IntoElement)]
pub(super) struct Dialogs(pub(super) Entity<TeamCard>, pub(super) Surface);

impl RenderOnce for Dialogs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Dialogs(view, surface) = self;
        view.update(cx, |card, cx| {
            let mut layer = div();
            if card.create_open && card.dialog_surface == surface {
                layer = layer.child(card.create_dialog(window, cx));
            }
            if surface == Surface::Page {
                // Keys reach a confirmation as soon as it opens: Escape
                // cancels, Enter confirms, and a typed name goes in its field.
                match &card.confirmation {
                    Some(confirmation) if !card.confirm_focused && !card.invite.open => {
                        card.confirm_focused = true;
                        if confirmation.type_to_confirm.is_some() {
                            card.confirm_input.update(cx, |input, cx| input.focus(cx));
                        } else {
                            let focus = card.dialog_focus.clone();
                            window.defer(cx, move |window, cx| window.focus(&focus, cx));
                        }
                    }
                    None => card.confirm_focused = false,
                    _ => {}
                }
                if card.invite.open {
                    layer = layer.child(card.invite_dialog(window, cx));
                } else if card.confirmation.is_some() {
                    layer = layer.child(card.confirm_dialog(window, cx));
                }
            }
            layer
        })
    }
}

/// The dialog's title and one line under it.
fn heading(title: impl Into<SharedString>, note: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(20.))
                .line_height(px(26.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(look::text())
                .child(title.into()),
        )
        .child(look::note(note))
}

fn footer() -> Div {
    div()
        .pt(px(4.))
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.))
}

impl TeamCard {
    fn create_dialog(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let creating = matches!(self.pending, Some((_, Kind::Create)));
        let typed = self.name.read(cx).value(cx);
        let typed = typed.trim();
        let preview = if typed.is_empty() {
            "New workspace"
        } else {
            typed
        };
        let enabled = !typed.is_empty() && self.pending.is_none();
        let card = look::dialog_card(460.)
            .id("workspace-create-dialog")
            .role(Role::Dialog)
            .aria_label("Create a workspace")
            .p(px(24.))
            .gap(px(18.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_create(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .child(avatar("new-workspace", preview, 44.).opacity(if typed.is_empty() {
                        0.5
                    } else {
                        1.
                    }))
                    .child(
                        look::close_button("workspace-create-close")
                            .on_click(cx.listener(|this, _, _, cx| this.close_create(cx))),
                    ),
            )
            .child(heading(
                "Create a workspace",
                "A workspace holds your team's repositories, agents and billing. You'll invite people next.",
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look::text())
                            .child("Workspace name"),
                    )
                    .child(look::field().child(div().flex_1().min_w_0().child(self.name.clone())))
                    .child(look::note("Usually your company or team. You can rename it later.")),
            )
            .when_some(self.error.clone(), |card, error| card.child(look::error(error)))
            .child(
                footer()
                    .child(
                        text_button("workspace-create-cancel", "Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_create(cx))),
                    )
                    .child(
                        small_primary(
                            "workspace-create-confirm",
                            if creating {
                                "Creating…"
                            } else {
                                "Create workspace"
                            },
                            enabled,
                        )
                        .h(px(34.))
                        .when(enabled, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| this.create_team(cx)))
                        }),
                    ),
            );
        look::dialog("workspace-create-scrim", window.viewport_size(), card)
    }

    fn confirm_dialog(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(confirmation) = self.confirmation.clone() else {
            return div().into_any_element();
        };
        let loading = confirmation.loading;
        let busy = !loading && matches!(self.pending, Some((_, Kind::Mutation | Kind::Admin(_))));
        let typed_ok = confirmation
            .type_to_confirm
            .as_ref()
            .is_none_or(|expected| self.confirm_input.read(cx).value(cx).trim() == expected.trim());
        let enabled = !loading && typed_ok && !busy;
        let is_delete = confirmation.destructive && confirmation.type_to_confirm.is_some();
        let mut card = look::dialog_card(480.)
            .id("workspace-confirm-dialog")
            .role(Role::AlertDialog)
            .aria_label(SharedString::from(confirmation.title.clone()))
            .p(px(24.))
            .gap(px(16.))
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.cancel_confirmation(cx),
                    "enter" if !event.is_held => this.confirm(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(heading(
                confirmation.title.clone(),
                confirmation.message.clone(),
            ));
        if !confirmation.details.is_empty() {
            let mut lines = div()
                .flex()
                .flex_col()
                .gap(px(if is_delete { 8. } else { 4. }))
                .px(px(14.))
                .py(px(12.))
                .rounded(px(look::RADIUS))
                .bg(if is_delete {
                    s::destructive_text().opacity(0.06)
                } else {
                    s::frame_bg()
                })
                .border_1()
                .border_color(if is_delete {
                    s::destructive_text().opacity(0.25)
                } else {
                    look::hairline()
                });
            for line in &confirmation.details {
                lines = lines.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(look::text())
                        .when(is_delete, |row| {
                            row.child(div().text_color(s::destructive_text()).child("•"))
                        })
                        .child(div().flex_1().min_w_0().child(line.clone())),
                );
            }
            card = card.child(lines);
        }
        if loading {
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(look::spinner("workspace-delete-preview-loading", 13.))
                    .child(look::note("Checking workspace resources…")),
            );
        }
        if let Some(expected) = &confirmation.type_to_confirm {
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .flex_wrap()
                            .text_size(px(13.))
                            .text_color(look::muted())
                            .child("Type")
                            .child(
                                div()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(look::hairline())
                                    .bg(s::frame_bg())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(look::text())
                                    .child(expected.clone()),
                            )
                            .child("to confirm"),
                    )
                    .child(
                        look::field()
                            .child(div().flex_1().min_w_0().child(self.confirm_input.clone())),
                    ),
            );
        }
        if let Some(error) = &self.error {
            card = card.child(look::error(error.clone()));
        }
        let action = if busy {
            "Working…".to_owned()
        } else {
            confirmation.action.clone()
        };
        let confirm = if confirmation.destructive {
            danger_fill("workspace-confirm-change", action, enabled)
        } else {
            small_primary("workspace-confirm-change", action, enabled).h(px(34.))
        };
        card = card.child(
            footer()
                .child(
                    text_button("workspace-cancel-change", "Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_confirmation(cx))),
                )
                .child(confirm.when(enabled, |button| {
                    button.on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                })),
        );
        look::dialog("workspace-confirm-scrim", window.viewport_size(), card)
    }
}

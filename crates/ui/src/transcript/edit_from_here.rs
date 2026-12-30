//! The pencil under a message you sent. The composer beside the transcript
//! answers it ([`crate::composer`]'s `rewind`).
use super::*;

pub(super) struct EditFromHere {
    pub(super) button: Option<AnyElement>,
    /// The chat is going back to this message: its footer stays up.
    pub(super) busy: bool,
}

impl Transcript {
    pub(super) fn edit_from_here(
        &self,
        row: &Row,
        coordinator: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> EditFromHere {
        let state = self.state.read(cx);
        let going = state.going_back_to.as_deref();
        let busy = going == Some(row.entry_id.as_ref());
        let offered = matches!(row.kind, RowKind::User { .. })
            && !coordinator
            && self.doc_override.is_none()
            // One at a time.
            && (busy || going.is_none())
            && state.can_go_back()
            && state.holds_message(&row.entry_id);
        EditFromHere {
            button: offered.then(|| self.edit_from_here_button(row, busy, theme, cx)),
            busy: offered && busy,
        }
    }

    fn edit_from_here_button(
        &self,
        row: &Row,
        busy: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry_id = row.entry_id.clone();
        let button = div()
            .id(SharedString::from(format!("edit-from-here-{entry_id}")))
            .debug_selector(|| "edit-from-here".into())
            .size(px(Theme::SPACE_MD * 2.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(Theme::CONTROL_RADIUS));
        if busy {
            return button
                .child(crate::loaders::retro_loader(
                    "edit-from-here-busy",
                    14.0,
                    theme.loader_glyph(),
                ))
                .into_any_element();
        }
        let label = tr(cx, msg::native::edit_from_here);
        let fade_key = format!("edit-from-here-hover-{entry_id}");
        button
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .bg(motion::hover_blend(
                &fade_key,
                gpui::transparent_black(),
                crate::theme::ink(0.08),
            ))
            .on_hover(motion::hover_listener(fade_key))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(TranscriptEvent::EditFromHere(entry_id.to_string()));
            }))
            .tip(label)
            .child(
                crate::icons::icon(crate::icons::PEN)
                    .size(px(14.0))
                    .text_color(theme.text_muted),
            )
            .into_any_element()
    }
}

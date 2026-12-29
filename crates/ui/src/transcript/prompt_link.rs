//! "Copy prompt link" on a message you sent: the message alone, never the
//! project it was written in.
use super::*;

impl Transcript {
    pub(super) fn prompt_link_button(
        &self,
        row: &Row,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let RowKind::User {
            sender: None,
            attachments,
            badges,
            ..
        } = &row.kind
        else {
            return None;
        };
        let text = row.copy_text.clone()?;
        let more = !attachments.is_empty() || !badges.is_empty();
        let id = SharedString::from(format!("copy-prompt-link-{}", row.entry_id));
        let label = tr(cx, msg::native::prompt_link_copy);
        Some(
            div()
                .id(id.clone())
                .size(px(Theme::SPACE_MD * 2.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(Theme::CONTROL_RADIUS))
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .bg(motion::hover_blend(
                    &id,
                    gpui::transparent_black(),
                    crate::theme::ink(0.08),
                ))
                .on_hover(motion::hover_listener(id))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    crate::shell::prompt_links::copy_prompt_link(&text, more, cx, |_, _| {});
                })
                .tip(label)
                .child(
                    crate::icons::icon(crate::icons::BROWSER_LINK)
                        .size(px(14.0))
                        .text_color(theme.text_muted),
                )
                .into_any_element(),
        )
    }
}

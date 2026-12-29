//! What a Diff tab says when there is nothing to show.
use super::*;

impl Changes {
    pub(super) fn render_empty(
        &self,
        no_chat: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chat = self.chat(self.state.read(cx));
        let base = self.base_ref.clone().unwrap_or_default();
        let title = match self.scope {
            DiffScope::Branch if chat.and_then(|chat| chat.branch.as_ref()) == Some(&base) => {
                tr(cx, |l| msg::native::diff_nothing_new_on(l, base))
            }
            DiffScope::Branch => tr(cx, |l| msg::native::diff_nothing_new(l, base)),
            DiffScope::LatestTurn => tr(cx, msg::native::diff_nothing_this_turn),
            DiffScope::WorkingTree => tr(cx, msg::native::diff_all_committed),
            DiffScope::History | DiffScope::Commit => "Empty commit".to_owned(),
        };
        // Work that is committed is one step away.
        let elsewhere = matches!(self.scope, DiffScope::WorkingTree | DiffScope::LatestTurn)
            && self.file_path.is_none()
            && self.base_ref.is_some()
            && !no_chat;
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .px(px(Theme::SPACE_LG))
            // Optically centered: a little above the middle.
            .pb(px(48.0))
            .child(
                div()
                    .size(px(44.0))
                    .mb(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(14.0))
                    .bg(theme.ink(0.05))
                    .child(
                        crate::icons::icon(scope_icon(self.scope))
                            .size(px(20.0))
                            .text_color(theme.text_muted),
                    ),
            )
            .child(
                div()
                    .text_center()
                    .text_size(px(13.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(SensitiveText::new(title)),
            )
            .when(self.scope == DiffScope::Branch, |empty| {
                empty.child(
                    div()
                        .text_center()
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .child(tr(cx, msg::native::diff_nothing_new_hint)),
                )
            })
            .when(elsewhere, |empty| {
                empty.child(
                    crate::settings::widgets::action_button(
                        theme,
                        crate::settings::widgets::ActionTone::Outlined,
                    )
                    .id("changes-show-branch")
                    .role(gpui::Role::Button)
                    .mt(px(10.0))
                    .child(tr(cx, msg::native::diff_show_branch))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_scope(DiffScope::Branch, cx);
                    })),
                )
            })
            .into_any_element()
    }
}

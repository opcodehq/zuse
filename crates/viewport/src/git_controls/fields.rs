//! How the panel frames what people type in it.
use super::*;

/// Where text starts in a frame, in line with the icon of the action below.
const TEXT_INSET: Pixels = px(10.);

impl GitControls {
    fn frame(&self, focused: bool) -> Div {
        let colors = self.colors;
        div()
            .w_full()
            .min_w_0()
            .rounded(px(7.))
            .border_1()
            .border_color(if focused {
                colors.text.opacity(0.35)
            } else {
                colors.border
            })
            .bg(colors.text.opacity(0.03))
            .text_size(px(12.))
            .line_height(px(18.))
    }

    pub(super) fn line_field(&self, input: &Entity<InputState>, window: &Window, cx: &App) -> Div {
        self.frame(input.focus_handle(cx).is_focused(window))
            .h(px(28.))
            .px(TEXT_INSET)
            .flex()
            .items_center()
            .child(privacy::editor(input))
    }

    /// Longer text, one part under the other, over a row of what can be done
    /// with it.
    pub(super) fn text_box(&self, focused: bool, parts: Vec<Div>, actions: Vec<AnyElement>) -> Div {
        let divider = self.colors.border;
        self.frame(focused)
            .flex()
            .flex_col()
            .children(parts.into_iter().enumerate().map(|(index, part)| {
                part.px(TEXT_INSET)
                    .py(px(6.))
                    .when(index > 0, |part| part.border_t_1().border_color(divider))
            }))
            .when(!actions.is_empty(), |frame| {
                frame.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(4.))
                        .pb(px(4.))
                        .children(actions),
                )
            })
    }
}
